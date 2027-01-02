using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.Json;
using System.Text.RegularExpressions;

namespace MdStudio.Core;

public enum SymbolKind { Local, Class, Function, Builtin, Keyword }
public record Suggestion(string Text, SymbolKind Kind);

public class LanguageDef
{
    public string[] Aliases { get; set; } = [];
    public string Keywords { get; set; } = "";
    public string Functions { get; set; } = "";
    public string Classes { get; set; } = "";
    public bool IgnoreCase { get; set; }
}

/// <summary>
/// 本地补全：内置词表 + 当前代码块里出现的标识符。
/// 未收录的语言也能补全块内标识符。语言服务器以后接在这一层之后。
/// </summary>
public class CompletionEngine
{
    readonly Dictionary<string, LanguageDef> _defs = new(StringComparer.OrdinalIgnoreCase);

    static readonly Regex Identifier = new(@"[\p{L}_][\p{L}\p{Nd}_]*");
    static readonly Regex ClassDecl = new(@"\b(?:class|struct|interface|enum|trait|record|type)\s+([\p{L}_][\p{L}\p{Nd}_]*)", RegexOptions.IgnoreCase);
    static readonly Regex FuncDecl = new(@"\b(?:def|function|func|fn|fun|sub|procedure)\s+(?:\([^)]*\)\s*)?([\p{L}_][\p{L}\p{Nd}_]*)|\b([\p{L}_][\p{L}\p{Nd}_]*)\s*\([^()]*\)\s*\{", RegexOptions.IgnoreCase);
    static readonly Regex Noise = new(@"""(?:\\.|[^""\\\n])*""|'(?:\\.|[^'\\\n])*'");

    public static CompletionEngine Load(string json)
    {
        var engine = new CompletionEngine();
        var map = JsonSerializer.Deserialize<Dictionary<string, LanguageDef>>(json,
            new JsonSerializerOptions { PropertyNameCaseInsensitive = true })!;
        foreach (var (name, def) in map)
        {
            engine._defs[name] = def;
            foreach (var alias in def.Aliases) engine._defs[alias] = def;
        }
        return engine;
    }

    public static CompletionEngine LoadFile(string path) => Load(File.ReadAllText(path));

    public static string PrefixAt(string code, int caret)
    {
        int start = caret;
        while (start > 0 && (char.IsLetterOrDigit(code[start - 1]) || code[start - 1] == '_')) start--;
        var prefix = code.Substring(start, caret - start);
        return prefix.Length > 0 && char.IsDigit(prefix[0]) ? "" : prefix;
    }

    public List<Suggestion> Suggest(string language, string code, int caret, int limit = 50)
    {
        var prefix = PrefixAt(code, caret);
        if (prefix.Length == 0) return [];

        // 去掉正在输入的这个词和字符串内容，避免把它们当成候选
        var source = Noise.Replace(code.Remove(caret - prefix.Length, prefix.Length), "\"\"");
        _defs.TryGetValue(language, out var def);

        var found = new Dictionary<string, SymbolKind>(def?.IgnoreCase == true ? StringComparer.OrdinalIgnoreCase : StringComparer.Ordinal);
        void Add(string word, SymbolKind kind) { if (word.Length > 1) found.TryAdd(word, kind); }

        foreach (Match m in ClassDecl.Matches(source)) Add(m.Groups[1].Value, SymbolKind.Class);
        var keywords = Words(def?.Keywords).ToHashSet(StringComparer.OrdinalIgnoreCase);
        foreach (Match m in FuncDecl.Matches(source))
        {
            var name = m.Groups[1].Success ? m.Groups[1].Value : m.Groups[2].Value;
            if (!keywords.Contains(name)) Add(name, SymbolKind.Function);
        }
        foreach (var w in Words(def?.Keywords)) Add(w, SymbolKind.Keyword);
        foreach (var w in Words(def?.Functions)) Add(w, SymbolKind.Builtin);
        foreach (var w in Words(def?.Classes)) Add(w, SymbolKind.Class);
        foreach (Match m in Identifier.Matches(source)) Add(m.Value, SymbolKind.Local);

        return found
            .Where(p => p.Key.StartsWith(prefix, StringComparison.OrdinalIgnoreCase) && p.Key != prefix)
            .OrderByDescending(p => p.Key.StartsWith(prefix, StringComparison.Ordinal))
            .ThenBy(p => p.Value)
            .ThenBy(p => p.Key.Length)
            .ThenBy(p => p.Key, StringComparer.Ordinal)
            .Take(limit)
            .Select(p => new Suggestion(p.Key, p.Value))
            .ToList();
    }

    static string[] Words(string? s) => (s ?? "").Split(' ', StringSplitOptions.RemoveEmptyEntries);
}
