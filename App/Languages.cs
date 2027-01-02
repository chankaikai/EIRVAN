using System;
using System.Collections.Generic;
using System.Linq;
using TextMateSharp.Grammars;

namespace Droping;

public record CodeLanguage(string Id, string Name, string? Scope)
{
    public override string ToString() => Name;
}

public static class Languages
{
    public static readonly RegistryOptions Registry = new(ThemeName.LightPlus);
    public static readonly List<CodeLanguage> All = Build();

    static List<CodeLanguage> Build()
    {
        var list = Registry.GetAvailableLanguages()
            .Where(l => l.Id != null)
            .Select(l => new CodeLanguage(l.Id, l.Aliases?.FirstOrDefault() ?? l.Id, Registry.GetScopeByLanguageId(l.Id)))
            .GroupBy(l => l.Id).Select(g => g.First())
            .OrderBy(l => l.Name, StringComparer.OrdinalIgnoreCase)
            .ToList();
        list.Insert(0, new CodeLanguage("", "纯文本", null));
        return list;
    }

    static readonly Dictionary<string, string> Short = new(StringComparer.OrdinalIgnoreCase)
    {
        ["py"] = "python", ["js"] = "javascript", ["ts"] = "typescript", ["c++"] = "cpp", ["cs"] = "csharp",
        ["c#"] = "csharp", ["sh"] = "shellscript", ["bash"] = "shellscript", ["rs"] = "rust", ["golang"] = "go",
        ["kt"] = "kotlin", ["rb"] = "ruby", ["md"] = "markdown", ["yml"] = "yaml"
    };

    public static CodeLanguage Find(string id)
    {
        var key = Short.TryGetValue(id, out var full) ? full : id;
        return All.FirstOrDefault(l => l.Id.Equals(key, StringComparison.OrdinalIgnoreCase))
               ?? new CodeLanguage(id, id, null);
    }

    public static List<CodeLanguage> Search(string query) =>
        string.IsNullOrWhiteSpace(query) ? All :
        All.Where(l => l.Name.Contains(query.Trim(), StringComparison.OrdinalIgnoreCase)
                       || l.Id.Contains(query.Trim(), StringComparison.OrdinalIgnoreCase)
                       || (Short.TryGetValue(query.Trim(), out var id) && l.Id == id))
           .OrderByDescending(l => Short.TryGetValue(query.Trim(), out var id) && l.Id == id)
           .ThenByDescending(l => l.Name.StartsWith(query.Trim(), StringComparison.OrdinalIgnoreCase))
           .ToList();
}
