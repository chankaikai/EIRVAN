using System;
using System.Collections.Generic;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;

namespace Droping.Core;

public enum BlockKind { Paragraph, Heading, Bullet, Ordered, Todo, Quote, Code, Divider, Image, Table, Raw }

public class Block
{
    public BlockKind Kind { get; set; } = BlockKind.Paragraph;
    public string Text { get; set; } = "";
    public List<Span> Spans { get; set; } = new();
    public int Level { get; set; } = 1;          // 标题级别
    public int Indent { get; set; }              // 列表缩进层级
    public int Number { get; set; } = 1;         // 有序列表起始号
    public bool Checked { get; set; }
    public string Language { get; set; } = "";
    public string Url { get; set; } = "";        // 图片地址
    public List<List<string>> Rows { get; set; } = new();   // 表格单元格（行内 Markdown）
    public string Separator { get; set; } = "";  // 表格对齐行，原样保留

    public bool IsText => Kind is BlockKind.Paragraph or BlockKind.Heading or BlockKind.Bullet
        or BlockKind.Ordered or BlockKind.Todo or BlockKind.Quote;
    public bool IsList => Kind is BlockKind.Bullet or BlockKind.Ordered or BlockKind.Todo;
}

public static class MarkdownFile
{
    static readonly Regex Fence = new(@"^ {0,3}(```+|~~~+)\s*(.*)$");
    static readonly Regex Heading = new(@"^(#{1,6})(?: +|$)");
    static readonly Regex Todo = new(@"^( *)[-*+] +\[([ xX])\](?: +|$)");
    static readonly Regex Bullet = new(@"^( *)[-*+](?: +|$)");
    static readonly Regex Ordered = new(@"^( *)(\d{1,9})[.)](?: +|$)");
    static readonly Regex Quote = new(@"^ {0,3}> ?");
    static readonly Regex Divider = new(@"^ {0,3}([-*_])( *\1){2,} *$");
    static readonly Regex Image = new(@"^!\[([^\]]*)\]\(([^)]*)\)\s*$");
    static readonly Regex TableRule = new(@"^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$");

    public static List<Block> Parse(string markdown)
    {
        var lines = markdown.Replace("\r\n", "\n").Split('\n');
        var blocks = new List<Block>();

        Block Text(BlockKind kind, string source)
        {
            var (text, spans) = Inline.Parse(source);
            var b = new Block { Kind = kind, Text = text, Spans = spans };
            blocks.Add(b);
            return b;
        }

        for (int i = 0; i < lines.Length; i++)
        {
            var line = lines[i];
            if (line.Trim().Length == 0) continue;
            Match m;
            if ((m = Fence.Match(line)).Success)
            {
                var fence = m.Groups[1].Value;
                var code = new List<string>();
                for (i++; i < lines.Length; i++)
                {
                    var t = lines[i].Trim();
                    if (t.StartsWith(fence) && t.All(c => c == fence[0])) break;
                    code.Add(lines[i]);
                }
                blocks.Add(new Block { Kind = BlockKind.Code, Language = m.Groups[2].Value.Trim(), Text = string.Join("\n", code) });
            }
            else if ((m = Heading.Match(line)).Success)
                Text(BlockKind.Heading, line[m.Length..]).Level = m.Groups[1].Length;
            else if (Divider.IsMatch(line))
                blocks.Add(new Block { Kind = BlockKind.Divider });
            else if ((m = Todo.Match(line)).Success)
            {
                var b = Text(BlockKind.Todo, line[m.Length..]);
                b.Indent = m.Groups[1].Length / 2;
                b.Checked = m.Groups[2].Value != " ";
            }
            else if ((m = Bullet.Match(line)).Success)
                Text(BlockKind.Bullet, line[m.Length..]).Indent = m.Groups[1].Length / 2;
            else if ((m = Ordered.Match(line)).Success)
            {
                var b = Text(BlockKind.Ordered, line[m.Length..]);
                b.Indent = m.Groups[1].Length / 2;
                b.Number = int.Parse(m.Groups[2].Value);
            }
            else if (Quote.IsMatch(line))
            {
                var quote = new List<string> { Quote.Replace(line, "", 1) };
                while (i + 1 < lines.Length && Quote.IsMatch(lines[i + 1])) quote.Add(Quote.Replace(lines[++i], "", 1));
                Text(BlockKind.Quote, string.Join("\n", quote));
            }
            else if ((m = Image.Match(line)).Success)
                blocks.Add(new Block { Kind = BlockKind.Image, Text = m.Groups[1].Value, Url = m.Groups[2].Value });
            else if (line.Contains('|') && i + 1 < lines.Length && lines[i + 1].Contains('-') && TableRule.IsMatch(lines[i + 1]))
            {
                var table = new Block { Kind = BlockKind.Table, Separator = lines[i + 1].Trim() };
                table.Rows.Add(Cells(line));
                for (i += 2; i < lines.Length && lines[i].Contains('|'); i++) table.Rows.Add(Cells(lines[i]));
                i--;
                blocks.Add(table);
            }
            else if (line.TrimStart().StartsWith('<') || line.StartsWith("    ") || line.StartsWith("[^"))
            {
                // 暂不支持的结构整块原样保存
                var raw = new List<string> { line };
                while (i + 1 < lines.Length && lines[i + 1].Trim().Length > 0) raw.Add(lines[++i]);
                blocks.Add(new Block { Kind = BlockKind.Raw, Text = string.Join("\n", raw) });
            }
            else
            {
                var para = new List<string> { line };
                while (i + 1 < lines.Length && lines[i + 1].Trim().Length > 0 && !StartsBlock(lines[i + 1]))
                    para.Add(lines[++i]);
                Text(BlockKind.Paragraph, string.Join("\n", para));
            }
        }
        if (blocks.Count == 0) blocks.Add(new Block());
        return blocks;
    }

    static bool StartsBlock(string l) =>
        Fence.IsMatch(l) || Heading.IsMatch(l) || Bullet.IsMatch(l) || Ordered.IsMatch(l) || Quote.IsMatch(l) || Divider.IsMatch(l);

    static List<string> Cells(string line)
    {
        var s = line.Trim();
        if (s.StartsWith('|')) s = s[1..];
        if (s.EndsWith('|') && !s.EndsWith("\\|")) s = s[..^1];
        return Regex.Split(s, @"(?<!\\)\|").Select(c => c.Trim().Replace("\\|", "|")).ToList();
    }

    /// <summary>段落开头恰好像块标记时加转义，避免下次打开变成别的块。</summary>
    static string Guard(string line)
    {
        if (Regex.IsMatch(line, @"^(#{1,6}( |$)|>|[-+]( |$))") || Divider.IsMatch(line)) return "\\" + line;
        var m = Regex.Match(line, @"^(\d{1,9})([.)])( |$)");
        return m.Success ? m.Groups[1].Value + "\\" + line[m.Groups[1].Length..] : line;
    }

    public static string Serialize(IReadOnlyList<Block> blocks)
    {
        var o = new StringBuilder();
        Block? previous = null;
        int number = 0;
        foreach (var b in blocks)
        {
            if (b.Kind == BlockKind.Paragraph && b.Text.Length == 0) continue;
            if (previous != null && !(previous.IsList && b.IsList)) o.Append('\n');
            var inline = b.IsText ? Inline.Serialize(b.Text, b.Spans) : "";
            var pad = new string(' ', b.Indent * 2);
            number = b.Kind == BlockKind.Ordered ? (previous?.Kind == BlockKind.Ordered ? number + 1 : b.Number) : 0;
            switch (b.Kind)
            {
                case BlockKind.Heading: o.Append('#', b.Level).Append(' ').Append(inline.Replace('\n', ' ')); break;
                case BlockKind.Bullet: o.Append(pad).Append("- ").Append(inline.Replace('\n', ' ')); break;
                case BlockKind.Ordered: o.Append(pad).Append(number).Append(". ").Append(inline.Replace('\n', ' ')); break;
                case BlockKind.Todo: o.Append(pad).Append(b.Checked ? "- [x] " : "- [ ] ").Append(inline.Replace('\n', ' ')); break;
                case BlockKind.Quote: o.Append("> ").Append(inline.Replace("\n", "\n> ")); break;
                case BlockKind.Divider: o.Append("---"); break;
                case BlockKind.Image: o.Append("![").Append(b.Text).Append("](").Append(b.Url).Append(')'); break;
                case BlockKind.Raw: o.Append(b.Text); break;
                case BlockKind.Code:
                    var fence = "```";
                    while (b.Text.Contains(fence)) fence += "`";
                    o.Append(fence).Append(b.Language).Append('\n');
                    if (b.Text.Length > 0) o.Append(b.Text).Append('\n');
                    o.Append(fence);
                    break;
                case BlockKind.Table:
                    for (int r = 0; r < b.Rows.Count; r++)
                    {
                        if (r > 0) o.Append('\n');
                        o.Append("| ").Append(string.Join(" | ", b.Rows[r].Select(c => c.Replace("|", "\\|")))).Append(" |");
                        if (r == 0) o.Append('\n').Append(b.Separator);
                    }
                    break;
                default:
                    o.Append(string.Join("\n", inline.Split('\n').Select(Guard))); break;
            }
            o.Append('\n');
            previous = b;
        }
        return o.ToString();
    }

    /// <summary>段落开头输入 "# "、"- " 等时，返回应转换成的块和要删掉的前缀长度。</summary>
    public static (Block Block, int Remove)? Shortcut(string textBeforeCaret)
    {
        var t = textBeforeCaret;
        Match m;
        if ((m = Regex.Match(t, @"^(#{1,6}) $")).Success) return (new Block { Kind = BlockKind.Heading, Level = m.Groups[1].Length }, t.Length);
        if (t is "- " or "* " or "+ ") return (new Block { Kind = BlockKind.Bullet }, 2);
        if (t is "[] " or "[ ] ") return (new Block { Kind = BlockKind.Todo }, t.Length);
        if (t is "> " or "》 ") return (new Block { Kind = BlockKind.Quote }, 2);
        if ((m = Regex.Match(t, @"^(\d{1,9})\. $")).Success) return (new Block { Kind = BlockKind.Ordered, Number = int.Parse(m.Groups[1].Value) }, t.Length);
        return null;
    }
}
