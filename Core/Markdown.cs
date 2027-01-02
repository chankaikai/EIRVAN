using System;
using System.Collections.Generic;
using System.Text.RegularExpressions;

namespace MdStudio.Core;

public enum LineKind { Text, Heading, Quote, Bullet, FenceOpen, Code, FenceClose }
public enum SpanKind { Bold, Italic, InlineCode }

/// <summary>行内样式。偏移量相对于行首；Marker 是标记符号的长度。</summary>
public record Span(SpanKind Kind, int Start, int Length, int Marker);

/// <summary>一行的结构。Prefix 是块级标记（如 "## "）的长度，Indent 是它前面的空格数。</summary>
public record LineInfo(LineKind Kind, int Level = 0, int Indent = 0, int Prefix = 0, string Language = "", int FenceLine = -1);

public static class MarkdownParser
{
    static readonly Regex Fence = new(@"^ {0,3}(```+|~~~+)\s*([^\s`]*)");
    static readonly Regex Heading = new(@"^(#{1,6}) +");
    static readonly Regex Quote = new(@"^( {0,3})> ?");
    static readonly Regex Bullet = new(@"^( *)[-*+] +");
    static readonly Regex Inline = new(@"(?<code>`[^`]+`)|(?<bold>\*\*(?!\s)(?:[^*]|\*(?!\*))+?(?<!\s)\*\*)|(?<italic>(?<![*\w])\*(?![\s*])[^*]+?(?<![\s*])\*(?!\*))");

    public static List<LineInfo> Parse(IReadOnlyList<string> lines)
    {
        var result = new List<LineInfo>(lines.Count);
        string? fence = null;
        string language = "";
        int fenceLine = -1;

        for (int i = 0; i < lines.Count; i++)
        {
            var line = lines[i];
            var f = Fence.Match(line);
            if (fence != null)
            {
                bool closes = f.Success && f.Groups[2].Value == "" && f.Groups[1].Value.StartsWith(fence)
                              && line.Trim() == f.Groups[1].Value;
                result.Add(new LineInfo(closes ? LineKind.FenceClose : LineKind.Code, Language: language, FenceLine: fenceLine));
                if (closes) fence = null;
                continue;
            }
            if (f.Success)
            {
                fence = f.Groups[1].Value;
                language = f.Groups[2].Value.ToLowerInvariant();
                fenceLine = i;
                result.Add(new LineInfo(LineKind.FenceOpen, Language: language, FenceLine: i));
                continue;
            }
            Match m;
            if ((m = Heading.Match(line)).Success)
                result.Add(new LineInfo(LineKind.Heading, Level: m.Groups[1].Length, Prefix: m.Length));
            else if ((m = Quote.Match(line)).Success)
                result.Add(new LineInfo(LineKind.Quote, Indent: m.Groups[1].Length, Prefix: m.Length - m.Groups[1].Length));
            else if ((m = Bullet.Match(line)).Success)
                result.Add(new LineInfo(LineKind.Bullet, Indent: m.Groups[1].Length, Prefix: m.Length - m.Groups[1].Length));
            else
                result.Add(new LineInfo(LineKind.Text));
        }
        return result;
    }

    public static IEnumerable<Span> Spans(string line, int from = 0)
    {
        foreach (Match m in Inline.Matches(line.Substring(Math.Min(from, line.Length))))
        {
            var (kind, marker) = m.Groups["code"].Success ? (SpanKind.InlineCode, 1)
                : m.Groups["bold"].Success ? (SpanKind.Bold, 2)
                : (SpanKind.Italic, 1);
            yield return new Span(kind, from + m.Index, m.Length, marker);
        }
    }
}
