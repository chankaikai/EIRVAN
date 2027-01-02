using System;
using System.Collections.Generic;
using System.Linq;
using System.Text;

namespace Droping.Core;

[Flags]
public enum Style { None = 0, Bold = 1, Italic = 2, Strike = 4, Code = 8 }

/// <summary>一段文字上的样式。Url 非空表示链接。文字本身永远不含 Markdown 标记。</summary>
public record Span(int Start, int Length, Style Style, string? Url = null)
{
    public int End => Start + Length;
}

/// <summary>编辑器内部的富文本：纯文字 + 样式区间。只在读写文件时才接触 Markdown。</summary>
public static class Inline
{
    // 每个字符的样式
    public static (Style Style, string? Url)[] Expand(int length, IEnumerable<Span> spans)
    {
        var map = new (Style, string?)[length];
        foreach (var s in spans)
            for (int i = Math.Max(0, s.Start); i < Math.Min(length, s.End); i++)
                map[i] = (map[i].Item1 | s.Style, s.Url ?? map[i].Item2);
        return map;
    }

    public static List<Span> Compress((Style Style, string? Url)[] map)
    {
        var spans = new List<Span>();
        for (int i = 0; i < map.Length;)
        {
            int j = i + 1;
            while (j < map.Length && map[j] == map[i]) j++;
            if (map[i].Style != Style.None || map[i].Url != null)
                spans.Add(new Span(i, j - i, map[i].Style, map[i].Url));
            i = j;
        }
        return spans;
    }

    public static List<Span> Slice(List<Span> spans, int from, int to) =>
        spans.Where(s => s.End > from && s.Start < to)
             .Select(s => s with { Start = Math.Max(s.Start, from) - from, Length = Math.Min(s.End, to) - Math.Max(s.Start, from) })
             .ToList();

    public static List<Span> Shift(IEnumerable<Span> spans, int by) =>
        spans.Select(s => s with { Start = s.Start + by }).ToList();

    /// <summary>文字改动后移动样式区间。extend 表示在样式末尾输入的字符是否沿用该样式。</summary>
    public static List<Span> ApplyEdit(List<Span> spans, int offset, int removed, int inserted, bool extend)
    {
        int length = spans.Count == 0 ? 0 : spans.Max(s => s.End);
        length = Math.Max(length, offset + removed);
        var map = Expand(length, spans).ToList();
        var carry = default((Style Style, string? Url));
        if (removed > 0 && inserted > 0) carry = map[offset];
        else if (extend && offset > 0 && offset <= map.Count)
        {
            carry = map[offset - 1];
            // 链接和行内代码不向后延伸
            bool inside = offset < map.Count && map[offset] == carry;
            if (!inside) carry = (carry.Style & ~Style.Code, null);
        }
        map.RemoveRange(offset, removed);
        map.InsertRange(offset, Enumerable.Repeat(carry, inserted));
        return Compress(map.ToArray());
    }

    public static List<Span> Toggle(List<Span> spans, int textLength, int start, int length, Style style)
    {
        var map = Expand(textLength, spans);
        int end = Math.Min(textLength, start + length);
        bool all = Enumerable.Range(start, Math.Max(0, end - start)).All(i => map[i].Style.HasFlag(style));
        for (int i = start; i < end; i++)
            map[i] = (all ? map[i].Style & ~style : map[i].Style | style, map[i].Url);
        return Compress(map);
    }

    /// <summary>
    /// 用户刚敲完闭合符号（如 **粗**）时，返回要删掉的两段标记和应加的样式。
    /// </summary>
    public static (int Open, int Close, int Marker, Style Style)? AutoFormat(string text, int caret)
    {
        foreach (var (marker, style) in new[] { ("**", Style.Bold), ("~~", Style.Strike), ("`", Style.Code), ("*", Style.Italic) })
        {
            int m = marker.Length, close = caret - m;
            if (close < 1 || string.CompareOrdinal(text, close, marker, 0, m) != 0) continue;
            int open = text.LastIndexOf(marker, close - 1, StringComparison.Ordinal);
            if (open < 0 || close - open - m < 1) continue;
            if (char.IsWhiteSpace(text[open + m]) || char.IsWhiteSpace(text[close - 1])) continue;
            // 单个 * 不能是 ** 的一部分，也不能把乘号当斜体
            if (marker == "*" && (text[close - 1] == '*' || text[open + 1] == '*' ||
                                  (open > 0 && (text[open - 1] == '*' || char.IsAsciiLetterOrDigit(text[open - 1]))))) continue;
            return (open, close, m, style);
        }
        return null;
    }

    public static (string Text, List<Span> Spans) Parse(string markdown)
    {
        var text = new StringBuilder();
        var spans = new List<Span>();
        ParseInto(markdown, text, spans);
        return (text.ToString(), Compress(Expand(text.Length, spans)));
    }

    record Open(char Char, int Length, int Start);

    static void ParseInto(string s, StringBuilder text, List<Span> spans)
    {
        var stack = new List<Open>();
        for (int i = 0; i < s.Length;)
        {
            char c = s[i];
            if (c == '\\' && i + 1 < s.Length && char.IsAscii(s[i + 1]) && (char.IsPunctuation(s[i + 1]) || char.IsSymbol(s[i + 1])))
            {
                text.Append(s[i + 1]); i += 2; continue;
            }
            if (c == '`')
            {
                int ticks = 1;
                while (i + ticks < s.Length && s[i + ticks] == '`') ticks++;
                int close = s.IndexOf(new string('`', ticks), i + ticks, StringComparison.Ordinal);
                if (close > 0)
                {
                    var code = s.Substring(i + ticks, close - i - ticks);
                    if (code.Length > 2 && code[0] == ' ' && code[^1] == ' ') code = code[1..^1];
                    spans.Add(new Span(text.Length, code.Length, Style.Code));
                    text.Append(code); i = close + ticks; continue;
                }
                text.Append('`', ticks); i += ticks; continue;
            }
            if (c == '[' && (i == 0 || s[i - 1] != '!'))
            {
                int mid = s.IndexOf("](", i + 1, StringComparison.Ordinal);
                int end = mid < 0 ? -1 : s.IndexOf(')', mid + 2);
                if (end > 0)
                {
                    int from = text.Length;
                    ParseInto(s.Substring(i + 1, mid - i - 1), text, spans);
                    spans.Add(new Span(from, text.Length - from, Style.None, s.Substring(mid + 2, end - mid - 2)));
                    i = end + 1; continue;
                }
            }
            if (c is '*' or '_' or '~')
            {
                int run = 1;
                while (i + run < s.Length && s[i + run] == c) run++;
                bool canClose = i > 0 && !char.IsWhiteSpace(s[i - 1]);
                bool canOpen = i + run < s.Length && !char.IsWhiteSpace(s[i + run]);
                if (c == '_')
                {
                    canClose &= i + run >= s.Length || !char.IsLetterOrDigit(s[i + run]);
                    canOpen &= i == 0 || !char.IsLetterOrDigit(s[i - 1]);
                }
                int left = run;
                while (canClose && left > 0)
                {
                    int top = stack.FindLastIndex(o => o.Char == c);
                    if (top < 0) break;
                    // *** 开头时加粗和斜体的内外顺序要到闭合时才知道
                    int twin = stack.FindIndex(o => o.Char == c && o.Start == stack[top].Start && o.Length == Math.Min(left, 2));
                    bool sibling = twin >= 0 && left < 3;
                    if (sibling && twin != top)
                    {
                        (stack[twin], stack[top]) = (stack[top], stack[twin]);
                    }
                    if (stack[top].Length > left) break;
                    // 两个连续符号不能拿来闭合单个符号，应当是里层新开的加粗
                    if (c != '~' && left == 2 && stack[top].Length == 1 && canOpen) break;
                    var o = stack[top];
                    var style = c == '~' ? Style.Strike : o.Length == 2 ? Style.Bold : Style.Italic;
                    spans.Add(new Span(o.Start, text.Length - o.Start, style));
                    // 交叉在里面的未闭合符号退回为普通文字
                    Literal(stack, top + 1, text, spans);
                    stack.RemoveAt(top);
                    left -= o.Length;
                }
                while (canOpen && left >= 2) { stack.Add(new Open(c, 2, text.Length)); left -= 2; }
                if (canOpen && left == 1 && c != '~') { stack.Add(new Open(c, 1, text.Length)); left = 0; }
                text.Append(c, left);
                i += run; continue;
            }
            text.Append(c); i++;
        }
        Literal(stack, 0, text, spans);
    }

    // 没有闭合的符号插回原位置
    static void Literal(List<Open> stack, int from, StringBuilder text, List<Span> spans)
    {
        for (int k = stack.Count - 1; k >= from; k--)
        {
            var o = stack[k];
            text.Insert(o.Start, new string(o.Char, o.Length));
            for (int n = 0; n < spans.Count; n++)
            {
                var sp = spans[n];
                if (sp.Start >= o.Start) spans[n] = sp with { Start = sp.Start + o.Length };
                else if (sp.End > o.Start) spans[n] = sp with { Length = sp.Length + o.Length };
            }
            stack.RemoveAt(k);
        }
    }

    static readonly (Style Style, string Marker)[] Wraps = { (Style.Bold, "**"), (Style.Italic, "*"), (Style.Strike, "~~") };

    public static string Serialize(string text, List<Span> spans)
    {
        var map = Expand(text.Length, spans);
        // 空白不能紧贴在强调标记内侧
        foreach (var (style, _) in Wraps)
            for (int i = 0; i < map.Length;)
            {
                if (!map[i].Style.HasFlag(style)) { i++; continue; }
                int a = i, b = i;
                while (b < map.Length && map[b].Style.HasFlag(style)) b++;
                i = b;
                while (a < b && char.IsWhiteSpace(text[a])) map[a++].Style &= ~style;
                while (b > a && char.IsWhiteSpace(text[b - 1])) map[--b].Style &= ~style;
            }

        var result = new StringBuilder();
        for (int i = 0; i < text.Length;)
        {
            var url = map[i].Url;
            int end = i + 1;
            while (end < text.Length && map[end].Url == url) end++;
            if (url != null) result.Append('[');
            SerializeRun(text, map, i, end, result);
            if (url != null) result.Append("](").Append(url).Append(')');
            i = end;
        }
        return result.ToString();
    }

    static void SerializeRun(string text, (Style Style, string? Url)[] map, int from, int to, StringBuilder o)
    {
        var open = new List<(Style Style, string Marker)>();
        for (int i = from; i < to;)
        {
            var style = map[i].Style;
            int end = i + 1;
            while (end < to && map[end].Style == style) end++;

            int keep = 0;
            while (keep < open.Count && style.HasFlag(open[keep].Style)) keep++;
            for (int k = open.Count - 1; k >= keep; k--) o.Append(open[k].Marker);
            open.RemoveRange(keep, open.Count - keep);
            // 持续时间长的样式放在外层
            foreach (var w in Wraps.Where(w => style.HasFlag(w.Style) && open.All(x => x.Style != w.Style))
                                   .OrderByDescending(w => Enumerable.Range(i, to - i).TakeWhile(k => map[k].Style.HasFlag(w.Style)).Count()))
            {
                o.Append(w.Marker);
                open.Add((w.Style, w.Marker));
            }

            var piece = text.Substring(i, end - i);
            if (style.HasFlag(Style.Code))
            {
                var fence = piece.Contains('`') ? "``" : "`";
                var pad = piece.Contains('`') ? " " : "";
                o.Append(fence).Append(pad).Append(piece).Append(pad).Append(fence);
            }
            else o.Append(Escape(piece));
            i = end;
        }
        for (int k = open.Count - 1; k >= 0; k--) o.Append(open[k].Marker);
    }

    static string Escape(string s)
    {
        var o = new StringBuilder(s.Length);
        for (int i = 0; i < s.Length; i++)
        {
            char c = s[i];
            bool escape = c is '\\' or '`' or '*' or '[' or ']'
                || (c == '_' && !(i > 0 && char.IsLetterOrDigit(s[i - 1]) && i + 1 < s.Length && char.IsLetterOrDigit(s[i + 1])))
                || (c == '~' && ((i + 1 < s.Length && s[i + 1] == '~') || (i > 0 && s[i - 1] == '~')));
            if (escape) o.Append('\\');
            o.Append(c);
        }
        return o.ToString();
    }
}
